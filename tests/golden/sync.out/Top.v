// Top  (sync.wire)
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
    wire Sync2_0_y;
    Sync2 Sync2_0 (.fclk(fclk), .frst(frst), .a(slow), .y(Sync2_0_y));
    always @(posedge clk) begin
        if (rst) begin
            slow <= 1'b0;
        end else begin
            slow <= a;
        end
    end
    assign x = slow;
    assign y = Sync2_0_y;
endmodule
