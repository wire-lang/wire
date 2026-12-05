`timescale 1ns / 1ps
// The extern module `DomainCast` of `async_fifo`: `y` is `x`, unchanged. The
// Wire source declares the two ports in different clock domains, so the read
// side reads the memory through this module.
/* verilator lint_off DECLFILENAME */
module domain_cast #(parameter W = 1) (
    input  wire [W-1:0] x,
    output wire [W-1:0] y
);
    assign y = x;
endmodule
