// Chain::<2>  (generate.wire)
`timescale 1ns / 1ns
module Chain__N_2 (
    input wire clk,
    input wire rst,
    input wire [7:0] d,
    output wire [7:0] q
);
    reg [7:0] r;
    initial r = 8'd0;
    wire [7:0] Chain_0_1_q;
    Chain__N_1 Chain_0_1 (.clk(clk), .rst(rst), .d(r), .q(Chain_0_1_q));
    always @(posedge clk) begin
        if (rst) begin
            r <= 8'd0;
        end else begin
            r <= d;
        end
    end
    assign q = Chain_0_1_q;
endmodule
