// Sync2::<Sys, Pix>  (<std>/cdc.wire)
`timescale 1ns / 1ns
module Sync2 (
    input wire pclk,
    input wire prst,
    input wire x,
    output wire y
);
    (* ASYNC_REG = "TRUE" *) reg first;
    initial first = 1'b0;
    (* ASYNC_REG = "TRUE" *) reg second;
    initial second = 1'b0;
    always @(posedge pclk) begin
        if (prst) begin
            first <= 1'b0;
            second <= 1'b0;
        end else begin
            first <= x;
            second <= first;
        end
    end
    assign y = second;
endmodule
