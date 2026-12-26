package dev.mockproxy.demo.a;

import java.util.LinkedHashMap;
import java.util.Map;

import org.springframework.beans.factory.annotation.Value;
import org.springframework.http.HttpStatus;
import org.springframework.http.ResponseEntity;
import org.springframework.web.bind.annotation.GetMapping;
import org.springframework.web.bind.annotation.RestController;

@RestController
public class CallController {

    private final BServiceClient bServiceClient;

    @Value("${server.port}")
    private int port;

    @Value("${spring.cloud.nacos.discovery.server-addr:}")
    private String nacosServerAddr;

    @Value("${spring.cloud.nacos.discovery.namespace:}")
    private String namespace;

    @Value("${spring.cloud.nacos.discovery.group:}")
    private String group;

    public CallController(BServiceClient bServiceClient) {
        this.bServiceClient = bServiceClient;
    }

    @GetMapping("/call-b")
    public ResponseEntity<Map<String, Object>> callB() {
        Map<String, Object> body = new LinkedHashMap<>();
        body.put("source", "a-service");
        body.put("port", port);
        body.put("nacosServerAddr", nacosServerAddr);
        body.put("namespace", namespace);
        body.put("group", group);

        try {
            Map<String, Object> bResponse = bServiceClient.hello();
            body.put("ok", true);
            body.put("b", bResponse);
            return ResponseEntity.ok(body);
        }
        catch (Exception ex) {
            Throwable root = rootCause(ex);
            body.put("ok", false);
            body.put("errorType", root.getClass().getName());
            body.put("error", root.getMessage());
            return ResponseEntity.status(HttpStatus.SERVICE_UNAVAILABLE).body(body);
        }
    }

    private static Throwable rootCause(Throwable throwable) {
        Throwable current = throwable;
        while (current.getCause() != null && current.getCause() != current) {
            current = current.getCause();
        }
        return current;
    }
}
