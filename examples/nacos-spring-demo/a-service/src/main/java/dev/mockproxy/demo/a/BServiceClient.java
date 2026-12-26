package dev.mockproxy.demo.a;

import java.util.Map;

import org.springframework.cloud.openfeign.FeignClient;
import org.springframework.web.bind.annotation.GetMapping;

/**
 * Business code is deliberately independent of Nacos: discovery, namespace,
 * group and credentials come from application.yml/environment variables.
 */
@FeignClient(name = "b-service")
public interface BServiceClient {

    @GetMapping("/hello")
    Map<String, Object> hello();
}
