`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire fclk,
    input wire frst,
    input wire a,
    output wire x,
    output wire y
);
    reg slow;
    initial slow = 1'b0;
    wire _t5;
    always @(posedge clk) begin
        if (rst) begin
            slow <= 1'b0;
        end else begin
            slow <= a;
        end
    end
    Sync2 _i0 (.fclk(fclk), .frst(frst), .a(slow), .y(_t5));
    assign x = slow;
    assign y = _t5;
endmodule
