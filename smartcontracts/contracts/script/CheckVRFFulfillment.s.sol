// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import "../lib/forge-std/src/Script.sol";
import {VRFCoordinatorV2} from "../src/VRFCoordinatorV2.sol";

contract CheckVRFFulfillmentScript is Script {
    function run() public {
        // Try to get staging VRF address first, then fall back to regular VRF_ADDRESS
        address vrfAddress;
        try vm.envAddress("STAGING_VRF_ADDRESS") returns (address addr) {
            vrfAddress = addr;
            console.log("Using STAGING_VRF_ADDRESS from environment");
        } catch {
            try vm.envAddress("VRF_ADDRESS") returns (address addr) {
                vrfAddress = addr;
                console.log("Using VRF_ADDRESS from environment");
            } catch {
                console.log("ERROR: No VRF_ADDRESS or STAGING_VRF_ADDRESS provided in environment.");
                return;
            }
        }
        
        // Additional validation
        if (vrfAddress == address(0)) {
            console.log("ERROR: VRF address is zero address. Please check your environment variables.");
            return;
        }
        
        console.log("Checking VRF fulfillment status at:", vrfAddress);
        
        // Create instance of VRFCoordinatorV2
        VRFCoordinatorV2 vrf = VRFCoordinatorV2(vrfAddress);
        
        // Get the current backend address
        address currentBackend = vrf.backend();
        console.log("Current VRF backend address:", currentBackend);
        
        // Check status of recent requests (adjust the range as needed)
        console.log("\n=== Checking Request Status ===");
        
        uint256 startRequestId = 30;
        uint256 endRequestId = 41; // Adjust based on how many requests have been made
        
        uint256 totalFulfilled = 0;
        uint256 totalPending = 0;
        
        console.log("ID | Requester | Fulfilled");
        console.log("-------------------------");
        
        for (uint256 i = startRequestId; i <= endRequestId; i++) {
            bool isFulfilled = vrf.fulfilled(i);
            address requester = vrf.requestToSender(i);
            
            // Only report if a valid request (requester not zero address)
            if (requester != address(0)) {
                string memory status = isFulfilled ? "YES" : "NO";
                console.log("%d | %s | %s", i, addressToString(requester), status);
                
                if (isFulfilled) {
                    totalFulfilled++;
                } else {
                    totalPending++;
                }
            }
        }
        
        console.log("\n=== Summary ===");
        console.log("Total Fulfilled: %d", totalFulfilled);
        console.log("Total Pending: %d", totalPending);
        
        if (totalPending > 0) {
            console.log("\nWARNING: There are unfulfilled requests! Check your backend.");
        }
    }
    
    // Helper function to format address as string
    function addressToString(address _addr) internal pure returns (string memory) {
        bytes32 value = bytes32(uint256(uint160(_addr)));
        bytes memory alphabet = "0123456789abcdef";
    
        bytes memory str = new bytes(42);
        str[0] = "0";
        str[1] = "x";
        
        for (uint256 i = 0; i < 20; i++) {
            str[2+i*2] = alphabet[uint8(value[i + 12] >> 4)];
            str[3+i*2] = alphabet[uint8(value[i + 12] & 0x0f)];
        }
        
        return string(str);
    }
}
